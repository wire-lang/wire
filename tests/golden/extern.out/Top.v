`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire rst_pix,
    input wire signed [7:0] a,
    input wire signed [7:0] b,
    output wire signed [31:0] p,
    output wire locked,
    output wire [7:0] frame,
    inout wire led
);
    wire clk_pix;
    wire clk_fb;
    reg [7:0] count;
    initial count = 8'd0;
    wire [7:0] _t0 = $unsigned(a);
    wire [7:0] _t1 = $unsigned(b);
    wire signed [31:0] _i1_p;
    wire [31:0] _t9 = $unsigned(_i1_p);
    wire _t5;
    wire [7:0] _t11 = count + 8'd1;
    wire _t13 = count[7];
    always @(posedge clk_pix) begin
        if (rst_pix) begin
            count <= 8'd0;
        end else begin
            count <= _t11;
        end
    end
    PLLE2_BASE #(.CLKFBOUT_MULT(10), .CLKOUT0_DIVIDE(40), .BANDWIDTH("OPTIMIZED")) pll (.CLKIN1(clk), .CLKFBIN(clk_fb), .CLKOUT0(clk_pix), .CLKFBOUT(clk_fb), .LOCKED(_t5));
    wire signed [7:0] _i1_a = $signed(_t0);
    wire signed [7:0] _i1_b = $signed(_t1);
    dsp_mac #(.WIDTH(8)) _i1 (.clk(clk), .rst(rst), .a(_i1_a), .b(_i1_b), .p(_i1_p));
    Pad _i2 (.o(_t13), .io(led));
    assign p = $signed(_t9);
    assign locked = _t5;
    assign frame = count;
endmodule
