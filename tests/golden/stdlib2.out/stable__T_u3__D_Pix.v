// stable::<u<3>, Pix>  (<std>/root.wire)
`timescale 1ns / 1ns
module stable__T_u3__D_Pix (
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire y
);
    reg armed;
    initial armed = 1'b0;
    wire [2:0] delay_0_y;
    delay__N_1__T_u3__D_Pix delay_0 (.pclk(pclk), .x(x), .y(delay_0_y));
    always @(posedge pclk) begin
        if (prst) begin
            armed <= 1'b0;
        end else begin
            armed <= 1'b1;
        end
    end
    assign y = ~armed | (x == delay_0_y);
endmodule
