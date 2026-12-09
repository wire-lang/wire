// Top  (extern.wire)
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
    wire pll_LOCKED;
    PLLE2_BASE #(.CLKFBOUT_MULT(10), .CLKOUT0_DIVIDE(40), .BANDWIDTH("OPTIMIZED")) pll (
        .CLKIN1(clk),
        .CLKFBIN(clk_fb),
        .CLKOUT0(clk_pix),
        .CLKFBOUT(clk_fb),
        .LOCKED(pll_LOCKED)
    );
    wire [7:0] a_u = $unsigned(a);
    wire [7:0] b_u = $unsigned(b);
    wire signed [7:0] Mac_0_a = $signed(a_u);
    wire signed [7:0] Mac_0_b = $signed(b_u);
    wire signed [31:0] Mac_0_p;
    wire [31:0] Mac_0_p_u = $unsigned(Mac_0_p);
    dsp_mac #(.WIDTH(8)) Mac_0 (.clk(clk), .rst(rst), .a(Mac_0_a), .b(Mac_0_b), .p(Mac_0_p));
    wire Pad_0_t0 = count[7];
    Pad Pad_0 (.o(Pad_0_t0), .io(led));
    always @(posedge clk_pix) begin
        if (rst_pix) begin
            count <= 8'd0;
        end else begin
            count <= count + 8'd1;
        end
    end
    assign p = $signed(Mac_0_p_u);
    assign locked = pll_LOCKED;
    assign frame = count;
endmodule
