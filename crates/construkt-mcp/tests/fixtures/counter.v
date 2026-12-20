// A 2-bit counter after synthesis, using SkyWater SKY130 cell names.
module counter (clk, rst_n, q);
  input clk;
  input rst_n;
  output [1:0] q;
  wire n1, n2;

  sky130_fd_sc_hd__dfrtp_1 q_reg_0_ (.CLK(clk), .D(n1), .RESET_B(rst_n), .Q(q[0]));
  sky130_fd_sc_hd__dfrtp_1 q_reg_1_ (.CLK(clk), .D(n2), .RESET_B(rst_n), .Q(q[1]));
  sky130_fd_sc_hd__inv_1 _1_ (.A(q[0]), .Y(n1));
  sky130_fd_sc_hd__xor2_1 _2_ (.A(q[0]), .B(q[1]), .X(n2));
endmodule
