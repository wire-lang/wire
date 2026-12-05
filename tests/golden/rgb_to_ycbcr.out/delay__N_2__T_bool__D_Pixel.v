`timescale 1ns / 1ns
module delay__N_2__T_bool__D_Pixel (
    input wire pix_clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire pix_rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire x,
    output wire out
);
    reg x_s1;
    reg x_s2;
    wire _t1 = x_s2;
    always @(posedge pix_clk) begin
        x_s1 <= x;
        x_s2 <= x_s1;
    end
    assign out = _t1;
endmodule
