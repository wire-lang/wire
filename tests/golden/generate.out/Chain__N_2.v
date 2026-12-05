`timescale 1ns / 1ns
module Chain__N_2 (
    input wire clk,
    input wire rst,
    input wire [7:0] d,
    output wire [7:0] q
);
    reg [7:0] r;
    initial r = 8'd0;
    wire [7:0] _t4;
    wire [7:0] _t1 = _t4;
    wire [7:0] _t3 = r;
    always @(posedge clk) begin
        if (rst) begin
            r <= 8'd0;
        end else begin
            r <= d;
        end
    end
    Chain__N_1 _i0_1 (.clk(clk), .rst(rst), .d(_t3), .q(_t4));
    assign q = _t1;
endmodule
